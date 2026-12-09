"use client";

import { useCallback, useContext, useEffect, useSyncExternalStore } from "react";

import {
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisRunCatalogSelector,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { fetchModalWindowCompletenessForSource } from "@/modules/inspector/public";
import { extractScenePhysicsMaterialPatch } from "@/shared/domain/analysis/sceneMaterialSync";
import { fetchRunScopedFourierSpectrumV1 } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  extractDispersionMaterialFromScene,
  parseNativeFourierSpectrumPayload,
  type DispersionMaterialConfig,
} from "./dispersionModel";
import {
  dispersionModuleStore,
  INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE,
} from "./dispersionStore";

let activeSyncedSpectrumKey: string | null = null;
let activeSyncedMaterialKey: string | null = null;
let inFlightSourceKey: string | null = null;

/**
 * Keeps `dispersionModuleStore` synchronized with the active session's native
 * FEM Fourier dispersion spectrum `I(k, f)` and scene material/field parameters
 * regardless of whether Charts, 2D, or 3D is currently mounted, scoped to the
 * active multi-session backend target.
 */
export function useDispersionSessionSync(): void {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeSourceId = activeSource?.id ?? null;
  const activeSourceKind = activeSource?.kind ?? null;
  const activeSourceRunId =
    activeSource && (activeSource.kind === "saved-run" || activeSource.kind === "active-study")
      ? activeSource.runId
      : null;
  const activeSourceFolderPath =
    activeSource?.kind === "saved-run" ? activeSource.folderPath : undefined;
  const activeSourceProjectId =
    activeSource?.kind === "saved-run" ? activeSource.projectId : undefined;
  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource),
  );
  const activeCatalogRunLifecycle = activeCatalogRun?.lifecycle ?? "";
  const activeCatalogRunRecoveryStatus = activeCatalogRun?.recovery_status ?? "";
  const activeCatalogRunRecoveredGenId = activeCatalogRun?.recovered_generation_id ?? "";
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

  useEffect(() => {
    if (!kernelApi) {
      activeSyncedSpectrumKey = null;
      activeSyncedMaterialKey = null;
      inFlightSourceKey = null;
      dispersionModuleStore.setNativeFourierSpectrum(null);
      return;
    }

    const apiBaseUrl =
      typeof kernelApi.getBaseUrl === "function" ? kernelApi.getBaseUrl() : "";
    const recoveryStateKey = `${activeCatalogRunLifecycle}:${activeCatalogRunRecoveryStatus}:${activeCatalogRunRecoveredGenId}`;
    const sourceKey = `${apiBaseUrl}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}::${activeSourceRunId ?? ""}::${recoveryStateKey}`;
    const currentSpectrum = dispersionModuleStore.get().nativeFourierSpectrum;
    if (
      (activeSyncedSpectrumKey === sourceKey && currentSpectrum !== null) ||
      inFlightSourceKey === sourceKey
    ) {
      return;
    }

    const controller = new AbortController();
    let alive = true;
    inFlightSourceKey = sourceKey;
    if (activeSyncedSpectrumKey !== sourceKey && currentSpectrum !== null) {
      dispersionModuleStore.setNativeFourierSpectrum(null);
    }

    const syncSceneMaterial = () => {
      if (activeSyncedMaterialKey === sourceKey) return;
      if (activeSourceKind === "saved-run") return;
      if (typeof kernelApi.model?.scene !== "function") return;
      if (dispersionModuleStore.get().userEditedMaterial) return;
      void kernelApi.model
        .scene({ signal: controller.signal })
        .then((scene) => {
          if (!alive || controller.signal.aborted) return;
          activeSyncedMaterialKey = sourceKey;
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
      const useRunScoped =
        activeSourceKind === "saved-run" &&
        activeSourceRunId &&
        activeSourceRunId !== "current" &&
        activeSourceRunId !== "run:current";
      if (useRunScoped) {
        const query =
          activeSourceFolderPath || activeSourceProjectId
            ? {
                ...(activeSourceFolderPath ? { folder_path: activeSourceFolderPath } : {}),
                ...(activeSourceProjectId ? { project_id: activeSourceProjectId } : {}),
              }
            : undefined;
        return fetchRunScopedFourierSpectrumV1(
          activeSourceRunId,
          query,
          { api: kernelApi, sessionless: true },
          { signal: controller.signal },
        );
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
        return fetchRunScopedFourierSpectrumV1(
          activeSourceRunId,
          undefined,
          { api: kernelApi, sessionless: true },
          { signal: controller.signal },
        );
      }
      return null;
    };

    void loadFourierSpectrum()
      .then((resource) => {
        if (!alive || controller.signal.aborted) return;
        activeSyncedSpectrumKey = sourceKey;
        const parsed =
          resource?.status === "ready"
            ? parseNativeFourierSpectrumPayload(resource.payload)
            : null;
        dispersionModuleStore.setNativeFourierSpectrum(parsed);
      })
      .catch(() => {
        if (!alive || controller.signal.aborted) return;
        dispersionModuleStore.setNativeFourierSpectrum(null);
      })
      .finally(() => {
        if (inFlightSourceKey === sourceKey) {
          inFlightSourceKey = null;
        }
      });

    return () => {
      alive = false;
      controller.abort();
      if (inFlightSourceKey === sourceKey) {
        inFlightSourceKey = null;
      }
    };
  }, [
    activeCatalogRunLifecycle,
    activeCatalogRunRecoveredGenId,
    activeCatalogRunRecoveryStatus,
    activeSessionScopeKey,
    activeSourceFolderPath,
    activeSourceId,
    activeSourceKind,
    activeSourceProjectId,
    activeSourceRunId,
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
