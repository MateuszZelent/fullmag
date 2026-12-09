"use client";

import { useCallback, useContext, useEffect, useSyncExternalStore } from "react";

import {
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisRunCatalogSelector,
  useAnalysisRunCatalogSync,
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
  useDispersionSelector,
} from "./dispersionStore";

let activeSyncedMaterialKey: string | null = null;

function useDispersionSourceScope() {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeSourceId = activeSource?.id ?? null;
  const activeSourceKind = activeSource?.kind ?? null;
  const activeSourceRunId =
    activeSource && (activeSource.kind === "saved-run" || activeSource.kind === "active-study")
      ? activeSource.runId
      : null;
  const catalogSessionRun = useAnalysisRunCatalogSelector((s) => s.activeSessionRunId);
  const explicitRunId = activeSourceRunId === "current" || activeSourceRunId === "run:current"
    ? null
    : activeSourceRunId;
  const requestedRun = explicitRunId ??
    (!activeSourceKind || activeSourceKind === "active-study" ? catalogSessionRun : null);
  const datasetId = useAnalysisContextSelector((s) => s.focus?.datasetId);
  const focusStageId = useAnalysisContextSelector((s) => s.focus?.stageId);
  const stageId = focusStageId ??
    (activeSource?.kind === "active-study" ? activeSource.stageId : undefined);
  const activeSourceFolderPath =
    activeSource?.kind === "saved-run" ? activeSource.folderPath : undefined;
  const activeSourceProjectId =
    activeSource?.kind === "saved-run" ? activeSource.projectId : undefined;
  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource),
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

  const apiBaseUrl = kernelApi?.getBaseUrl?.() ?? "";
  const materialSourceKey = JSON.stringify([
    apiBaseUrl, activeSessionScopeKey, activeSourceId, requestedRun, activeSourceFolderPath,
    activeSourceProjectId,
  ]);
  const sourceKey = kernelApi ? JSON.stringify([
    materialSourceKey, stageId, datasetId, activeCatalogRun?.recovered_generation_id,
  ]) : null;

  return {
    kernelApi, apiBaseUrl, activeSource, activeSourceKind,
    activeSourceFolderPath, activeSourceProjectId, activeSessionScopeKey, catalogSessionRun,
    activeCatalogRun, catalogRevision, datasetId, explicitRunId, requestedRun, stageId,
    sourceKey, materialSourceKey,
  };
}

export function useScopedDispersionSpectra() {
  const { apiBaseUrl, sourceKey } = useDispersionSourceScope();
  const nativeFourierSpectrum = useDispersionSelector((s) =>
    s.nativeSourceKey === sourceKey ? s.nativeFourierSpectrum : null,
  );
  const nativeBlochDispersion = useDispersionSelector((s) =>
    s.nativeSourceKey === sourceKey ? s.nativeBlochDispersion : null,
  );
  const selectedMode = useDispersionSelector((s) =>
    s.nativeSourceKey === sourceKey ? s.selectedFourierMode : null,
  );
  const diagnosticsPrefix = JSON.stringify([apiBaseUrl, sourceKey]);
  const windowCompleteness = useDispersionSelector((s) =>
    s.windowDiagnostics.sourceKey?.startsWith(`${diagnosticsPrefix}:`) ? s.windowDiagnostics.completeness : null,
  );
  return { nativeFourierSpectrum, nativeBlochDispersion, selectedMode, windowCompleteness, sourceKey };
}

/** One owner in the Analyze host, shared by Charts and its dock panels. */
export function DispersionSyncController(): null {
  useAnalysisRunCatalogSync("analysis.dispersion");
  useDispersionSessionSync();
  return null;
}

export function useDispersionSessionSync(): void {
  const {
    kernelApi, apiBaseUrl, activeSource, activeSourceKind,
    activeSourceFolderPath, activeSourceProjectId, activeSessionScopeKey, catalogSessionRun,
    activeCatalogRun, catalogRevision, datasetId, explicitRunId, requestedRun, stageId,
    sourceKey, materialSourceKey,
  } = useDispersionSourceScope();

  useEffect(() => {
    dispersionModuleStore.setNativeSourceKey(sourceKey);
    if (!kernelApi || !sourceKey) {
      activeSyncedMaterialKey = null;
      dispersionModuleStore.resetSyncedMaterial();
      return;
    }
    const controller = new AbortController();
    const isCurrent = () =>
      !controller.signal.aborted && dispersionModuleStore.get().nativeSourceKey === sourceKey;
    if (activeSyncedMaterialKey !== materialSourceKey) {
      dispersionModuleStore.resetSyncedMaterial();
    }

    const syncSceneMaterial = () => {
      if (activeSyncedMaterialKey === materialSourceKey) return;
      if (activeSourceKind && activeSourceKind !== "active-study") return;
      if (explicitRunId && catalogSessionRun && explicitRunId !== catalogSessionRun) return;
      if (typeof kernelApi.model?.scene !== "function") return;
      if (dispersionModuleStore.get().userEditedMaterial) return;
      void kernelApi.model
        .scene({ signal: controller.signal })
        .then((scene) => {
          if (!isCurrent()) return;
          activeSyncedMaterialKey = materialSourceKey;
          const sceneDoc =
            scene && typeof scene === "object" && "scene_document" in scene &&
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
    };

    syncSceneMaterial();

    const loadFourierSpectrum = async () => {
      if (activeSourceKind && activeSourceKind !== "saved-run" && activeSourceKind !== "active-study") return null;
      const useRunScoped = explicitRunId && (
        activeSourceKind === "saved-run" ||
        (catalogSessionRun && catalogSessionRun !== explicitRunId)
      );
      // A run spectrum does not identify a dataset by itself.
      if (datasetId && !stageId) return null;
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
        return fetchRunV2ThenV1(explicitRunId, query);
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
      if (requestedRun) return fetchRunV2ThenV1(requestedRun, undefined);
      return null;
    };

    const loadBlochDispersion = async () => {
      if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
        return null;
      }
      return loadNativeBlochDispersionForSource(
        activeSource,
        {
          stageId,
          datasetId,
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
      .then((resource) => {
        if (!isCurrent() || resource?.status !== "ready") return;
        const previous = dispersionModuleStore.get().nativeFourierSpectrum;
        if (resource.revision && previous?.artifactRevision === resource.revision &&
            previous.generationId === (resource.generation_id ?? undefined) &&
            previous.stageId === (resource.stage_id ?? undefined)) return;
        const parsed = parseNativeFourierSpectrumPayload(resource.payload, {
          runId: resource.run_id ?? requestedRun ?? undefined,
          generationId: resource.generation_id ?? undefined,
        });
        if (!parsed) return;
        if (requestedRun && parsed.runId !== requestedRun) return;
        if (resource.run_id && parsed.runId !== resource.run_id) return;
        if (resource.generation_id && parsed.generationId !== resource.generation_id) return;
        if (stageId && resource.stage_id !== stageId) return;
        dispersionModuleStore.setNativeFourierSpectrum({
          ...parsed,
          artifactRevision: resource.revision ?? undefined,
          stageId: resource.stage_id ?? undefined,
        });
      })
      .catch(() => undefined);

    void loadBlochDispersion()
      .then((payload) => {
        if (isCurrent() && payload) dispersionModuleStore.setNativeBlochDispersion(payload);
      })
      .catch(() => undefined);

    return () => controller.abort();
  }, [
    activeSessionScopeKey,
    activeSource,
    activeSourceFolderPath,
    activeSourceKind,
    activeSourceProjectId,
    catalogRevision,
    catalogSessionRun,
    datasetId,
    explicitRunId,
    kernelApi,
    materialSourceKey,
    requestedRun,
    sourceKey,
    stageId,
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

    const diagSourceKey = `${JSON.stringify([apiBaseUrl, sourceKey])}:${catalogRevision}`;
    const prevDiag = dispersionModuleStore.get().windowDiagnostics;
    if (prevDiag.sourceKey === diagSourceKey) {
      return;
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
      runId: requestedRun ?? activeCatalogRun?.run_id ?? null,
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
    activeSourceKind,
    activeSourceProjectId,
    apiBaseUrl,
    catalogRevision,
    kernelApi,
    requestedRun,
    sourceKey,
  ]);
}
