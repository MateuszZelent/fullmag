"use client";

import { useContext, useEffect, useRef } from "react";

import {
  extractRunIdFromAnalysisSource,
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { fetchModalWindowCompletenessForSource } from "@/modules/inspector/public";
import { extractScenePhysicsMaterialPatch } from "@/shared/domain/analysis/sceneMaterialSync";
import {
  loadNativeEigenModesForSource,
  selectEigenModeIntoContext,
} from "./eigensolveModel";
import {
  eigensolveModuleStore,
  INITIAL_NATIVE_EIGEN_MODES_STATE,
  INITIAL_WINDOW_DIAGNOSTICS_STATE,
  resolveEigensolveSourceKeys,
  useEigensolveApiScope,
} from "./eigensolveStore";

let lastSyncedMaterialSourceKey: string | null = null;
let inFlightModesSourceKey: string | null = null;

export interface UseEigensolveSessionSyncOptions {
  /** Whether to sync live scene material parameters (Ms, H0, alpha, D_int) from `/model/scene`. */
  readonly syncMaterial?: boolean;
}

/**
 * Synchronizes native eigenmodes, initial spatial mode selection, and (when
 * requested by the Mode & Stiffness panel) scene material parameters into
 * `eigensolveModuleStore` across Charts, 2D, and 3D views without redundant
 * network fetches, scoped to the active multi-session backend target.
 */
export function useEigensolveSessionSync(
  options: UseEigensolveSessionSyncOptions = {},
): void {
  const { syncMaterial = false } = options;
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeSourceId = activeSource?.id ?? null;
  const activeResultFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const focusDatasetId = useAnalysisContextSelector((s) => s.focus?.datasetId ?? null);
  const focusStageId = useAnalysisContextSelector((s) => s.focus?.stageId ?? null);
  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource),
  );
  const { activeSessionId, activeSessionScopeKey } = useEigensolveApiScope(kernelApi);
  const lastSyncedActiveFieldRefId = useRef<string | null>(null);

  const { apiBaseUrl, pinnedSourceId, diagSourceKey } =
    resolveEigensolveSourceKeys({
      activeSourceId,
      api: kernelApi,
      activeSessionId,
      activeSessionScopeKey,
      focusDatasetId,
      focusStageId,
      catalogRevision,
    });
  const activeRunPublicationKey = activeCatalogRun
    ? [
        ...(activeSource?.kind === "active-study" ? [`catalog=${catalogRevision}`] : []),
        activeCatalogRun.lifecycle ?? "",
        activeCatalogRun.recovery_status ?? "",
        activeCatalogRun.recovered_generation_id ?? "",
        activeCatalogRun.capabilities.has_eigenmodes ? "1" : "0",
        activeCatalogRun.capabilities.has_fourier_spectrum ? "1" : "0",
        activeCatalogRun.mode_count ?? "",
        activeCatalogRun.saved_mode_count ?? "",
      ].join("|")
    : null;
  const modesFetchKey =
    pinnedSourceId && activeRunPublicationKey
      ? `${pinnedSourceId}::pub=${activeRunPublicationKey}`
      : pinnedSourceId;

  useEffect(() => {
    eigensolveModuleStore.bindSelectionOwner(pinnedSourceId);
  }, [pinnedSourceId]);

  // Sync scene physics parameters (Ms, H0, alpha, D_int, Aex, d_nm) into the
  // right-hand Mode & Stiffness panel instead of keeping Permalloy defaults.
  // Skipped for offline `saved-run` sources so an unrelated live session's
  // scene never bleeds into a saved run inspection.
  useEffect(() => {
    if (!syncMaterial) return;
    if (activeSource?.kind === "saved-run") return;
    if (!kernelApi || typeof kernelApi.model?.scene !== "function") return;
    const materialKey = `${apiBaseUrl ?? ""}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}`;
    if (lastSyncedMaterialSourceKey === materialKey) return;

    const controller = new AbortController();
    let alive = true;

    void kernelApi.model
      .scene({ signal: controller.signal })
      .then((scene) => {
        if (!alive || controller.signal.aborted) return;
        lastSyncedMaterialSourceKey = materialKey;
        const patch = extractScenePhysicsMaterialPatch(scene);
        if (patch) {
          eigensolveModuleStore.patchMaterial({
            ...(patch.Ms != null ? { Ms: patch.Ms } : {}),
            ...(patch.Aex != null ? { Aex: patch.Aex } : {}),
            ...(patch.H0_mT != null ? { H0_mT: patch.H0_mT } : {}),
            ...(patch.alpha != null ? { alpha: patch.alpha } : {}),
            ...(patch.d_nm != null ? { d_nm: patch.d_nm } : {}),
            ...(patch.D_int_mJpm2 != null ? { D_int_mJpm2: patch.D_int_mJpm2 } : {}),
            ...(patch.gamma != null ? { gamma: patch.gamma } : {}),
          });
        }
      })
      .catch(() => {
        // Keep existing defaults if the scene endpoint is unavailable (e.g. offline run).
      });

    return () => {
      alive = false;
      controller.abort();
    };
  }, [activeSessionScopeKey, activeSource?.kind, activeSourceId, apiBaseUrl, kernelApi, syncMaterial]);

  // Load native eigen_spectrum manifest/items whenever a saved-run or active-study is active,
  // even when the user opens directly into 2D or 3D without mounting Charts.
  useEffect(() => {
    if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
      eigensolveModuleStore.patchState({ nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE });
      inFlightModesSourceKey = null;
      return;
    }

    if (!pinnedSourceId || !modesFetchKey) {
      return;
    }

    const current = eigensolveModuleStore.get().nativeModes;
    if (
      (current.sourceId === pinnedSourceId &&
        (current.publicationKey ?? null) === activeRunPublicationKey &&
        (current.status === "ready" || current.status === "loading")) ||
      inFlightModesSourceKey === modesFetchKey
    ) {
      return;
    }

    const controller = new AbortController();
    let alive = true;
    inFlightModesSourceKey = modesFetchKey;

    eigensolveModuleStore.startNativeModesLoad(pinnedSourceId, activeRunPublicationKey);

    void loadNativeEigenModesForSource(
      activeSource,
      {
        preferredDatasetId: focusDatasetId,
        preferredStageId: focusStageId,
        clientOptions: {
          ...(kernelApi ? { api: kernelApi } : {}),
          ...(activeSessionScopeKey ? { sessionScopeKey: activeSessionScopeKey } : {}),
          sessionless: true,
        },
      },
      controller.signal,
    )
      .then((loaded) => {
        if (!alive || controller.signal.aborted) return;
        if (loaded.modes.length === 0 && activeCatalogRun?.capabilities.has_eigenmodes) {
          throw new Error(
            "The run catalog declares eigenmodes, but no complete eigenmode dataset is currently published.",
          );
        }
        eigensolveModuleStore.patchState({
          nativeModes: {
            sourceId: pinnedSourceId,
            publicationKey: activeRunPublicationKey,
            status: "ready",
            modes: loaded.modes,
            error: null,
          },
        });
        // Auto-select the first mode with a saved spatial vector when no spatial ref
        // is active yet so switching to 2D/3D immediately shows a real mode profile.
        const activeRef = analysisContext.get().activeResultFieldRef;
        if (
          loaded.modes.length > 0 &&
          (!activeRef || activeRef.sourceId !== activeSource.id)
        ) {
          const initialMode =
            loaded.modes.find((m) => m.hasSpatialVector) ?? loaded.modes[0]!;
          eigensolveModuleStore.bindSelectionOwner(pinnedSourceId);
          eigensolveModuleStore.patchState({ selectedModeId: initialMode.id });
          selectEigenModeIntoContext(initialMode, analysisContext);
        } else if (
          loaded.modes.length > 0 &&
          activeRef &&
          activeRef.sourceKind === "eigen-mode" &&
          activeRef.sourceId === activeSource.id
        ) {
          const matched =
            (activeRef.modeId ? loaded.modes.find((m) => m.id === activeRef.modeId) : undefined) ??
            (activeRef.modeIndex != null
              ? loaded.modes.find(
                  (m) =>
                    m.modeIndex === activeRef.modeIndex &&
                    (activeRef.sampleIndex == null || (m.sampleIndex ?? 0) === activeRef.sampleIndex),
                )
              : undefined);
          if (matched) {
            lastSyncedActiveFieldRefId.current = activeRef.id;
            eigensolveModuleStore.setSelectedModeForOwner(pinnedSourceId, matched.id);
          }
        }
      })
      .catch((err) => {
        if (!alive || controller.signal.aborted) return;
        const message =
          err instanceof Error ? err.message : "Failed to load eigenmode spectrum manifest.";
        eigensolveModuleStore.failNativeModesLoad(
          pinnedSourceId,
          activeRunPublicationKey,
          message,
        );
      })
      .finally(() => {
        if (inFlightModesSourceKey === modesFetchKey) {
          inFlightModesSourceKey = null;
        }
      });

    return () => {
      alive = false;
      controller.abort();
      if (inFlightModesSourceKey === modesFetchKey) {
        inFlightModesSourceKey = null;
      }
    };
  }, [
    activeRunPublicationKey,
    activeSessionId,
    activeSessionScopeKey,
    activeSource,
    analysisContext,
    focusDatasetId,
    focusStageId,
    kernelApi,
    modesFetchKey,
    pinnedSourceId,
  ]);

  // Reconcile cross-module eigen-mode selection jumps (e.g. clicking a mode in
  // Dispersion -> Eigensolve) when `activeResultFieldRef` switches to another mode
  // on the same active source.
  useEffect(() => {
    if (
      !activeResultFieldRef ||
      activeResultFieldRef.sourceKind !== "eigen-mode" ||
      !activeSource ||
      activeResultFieldRef.sourceId !== activeSource.id
    ) {
      return;
    }
    if (lastSyncedActiveFieldRefId.current === activeResultFieldRef.id) {
      return;
    }
    const nativeModes = eigensolveModuleStore.get().nativeModes.modes;
    if (nativeModes.length === 0) return;
    const matched =
      (activeResultFieldRef.modeId
        ? nativeModes.find((m) => m.id === activeResultFieldRef.modeId)
        : undefined) ??
      (activeResultFieldRef.modeIndex != null
        ? nativeModes.find(
            (m) =>
              m.modeIndex === activeResultFieldRef.modeIndex &&
              (activeResultFieldRef.sampleIndex == null ||
                (m.sampleIndex ?? 0) === activeResultFieldRef.sampleIndex),
          )
        : undefined);
    if (!matched) return;
    lastSyncedActiveFieldRefId.current = activeResultFieldRef.id;
    eigensolveModuleStore.setSelectedModeForOwner(pinnedSourceId, matched.id);
  }, [activeResultFieldRef, activeSource, pinnedSourceId]);

  useEffect(() => {
    const isNonModalExternalSource = Boolean(
      activeSource &&
        activeSource.kind !== "saved-run" &&
        activeSource.kind !== "active-study",
    );
    const runId = extractRunIdFromAnalysisSource(activeSource);
    const isActiveSessionStudy = Boolean(
      !activeSource ||
        activeSource.kind === "active-study" ||
        activeCatalogRun?.is_active_session_run,
    );
    if (!kernelApi || isNonModalExternalSource || (!activeSource && !activeCatalogRun)) {
      eigensolveModuleStore.patchState({
        windowDiagnostics: INITIAL_WINDOW_DIAGNOSTICS_STATE,
      });
      return;
    }

    if (eigensolveModuleStore.get().windowDiagnostics.sourceKey === diagSourceKey) {
      return;
    }

    const controller = new AbortController();
    let alive = true;
    const query =
      activeSource && activeSource.kind === "saved-run"
        ? {
            ...(activeSource.folderPath ? { folder_path: activeSource.folderPath } : {}),
            ...(activeSource.projectId ? { project_id: activeSource.projectId } : {}),
          }
        : undefined;

    void fetchModalWindowCompletenessForSource({
      api: kernelApi,
      runId: runId ?? activeCatalogRun?.run_id ?? null,
      isActiveSessionStudy,
      query,
      fallbackModeCount: activeCatalogRun?.mode_count ?? null,
      signal: controller.signal,
    })
      .then((res) => {
        if (!alive || controller.signal.aborted) return;
        eigensolveModuleStore.patchState({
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
  }, [activeCatalogRun, activeSource, diagSourceKey, kernelApi]);
}
