"use client";

import { useContext, useEffect } from "react";

import {
  analysisContextStore,
  useAnalysisContextSelector,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { extractScenePhysicsMaterialPatch } from "@/shared/domain/analysis/sceneMaterialSync";
import {
  loadNativeEigenModesForSource,
  selectEigenModeIntoContext,
} from "./eigensolveModel";
import {
  eigensolveModuleStore,
  INITIAL_NATIVE_EIGEN_MODES_STATE,
} from "./eigensolveStore";

let lastSyncedMaterialSourceKey: string | null = null;
let inFlightModesSourceId: string | null = null;

/**
 * Synchronizes native eigenmodes, initial spatial mode selection, and scene
 * material parameters into `eigensolveModuleStore` across Charts, 2D, and 3D
 * views without redundant network fetches.
 */
export function useEigensolveSessionSync(): void {
  const kernel = useContext(KernelContext);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeSourceId = activeSource?.id ?? null;

  // Sync scene physics parameters (Ms, H0, alpha, D_int, Aex, d_nm) into the
  // right-hand Mode & Stiffness panel instead of keeping Permalloy defaults.
  useEffect(() => {
    if (!kernel) return;
    const sourceKey = activeSourceId ?? "__current_session__";
    if (lastSyncedMaterialSourceKey === sourceKey) return;

    const controller = new AbortController();
    let alive = true;

    void kernel.api.model
      .scene({ signal: controller.signal })
      .then((scene) => {
        if (!alive || controller.signal.aborted) return;
        lastSyncedMaterialSourceKey = sourceKey;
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
  }, [activeSourceId, kernel]);

  // Load native eigen_spectrum manifest/items whenever a saved-run or active-study is active,
  // even when the user opens directly into 2D or 3D without mounting Charts.
  useEffect(() => {
    if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
      eigensolveModuleStore.patchState({ nativeModes: INITIAL_NATIVE_EIGEN_MODES_STATE });
      inFlightModesSourceId = null;
      return;
    }

    const pinnedSourceId = activeSource.id;
    const current = eigensolveModuleStore.get().nativeModes;
    if (
      (current.sourceId === pinnedSourceId &&
        (current.status === "ready" || current.status === "loading")) ||
      inFlightModesSourceId === pinnedSourceId
    ) {
      return;
    }

    const controller = new AbortController();
    let alive = true;
    inFlightModesSourceId = pinnedSourceId;

    eigensolveModuleStore.patchState({
      nativeModes: {
        sourceId: pinnedSourceId,
        status: "loading",
        modes: [],
        error: null,
      },
    });

    void loadNativeEigenModesForSource(activeSource, {}, controller.signal)
      .then((loaded) => {
        if (!alive || controller.signal.aborted) return;
        eigensolveModuleStore.patchState({
          nativeModes: {
            sourceId: pinnedSourceId,
            status: "ready",
            modes: loaded.modes,
            error: null,
          },
        });
        // Auto-select the first mode with a saved spatial vector when no spatial ref
        // is active yet so switching to 2D/3D immediately shows a real mode profile.
        const activeRef = analysisContextStore.get().activeResultFieldRef;
        if (
          loaded.modes.length > 0 &&
          (!activeRef || activeRef.sourceId !== pinnedSourceId)
        ) {
          const initialMode =
            loaded.modes.find((m) => m.hasSpatialVector) ?? loaded.modes[0]!;
          eigensolveModuleStore.patchState({ selectedModeId: initialMode.id });
          selectEigenModeIntoContext(initialMode, analysisContextStore);
        }
      })
      .catch((err) => {
        if (!alive || controller.signal.aborted) return;
        const message =
          err instanceof Error ? err.message : "Failed to load eigenmode spectrum manifest.";
        eigensolveModuleStore.patchState({
          nativeModes: {
            sourceId: pinnedSourceId,
            status: "error",
            modes: [],
            error: message,
          },
        });
      })
      .finally(() => {
        if (inFlightModesSourceId === pinnedSourceId) {
          inFlightModesSourceId = null;
        }
      });

    return () => {
      alive = false;
      controller.abort();
      if (inFlightModesSourceId === pinnedSourceId) {
        inFlightModesSourceId = null;
      }
    };
  }, [activeSource]);
}
