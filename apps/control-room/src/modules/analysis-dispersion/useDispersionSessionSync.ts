"use client";

import { useContext, useEffect } from "react";

import { useAnalysisContextSelector } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { extractScenePhysicsMaterialPatch } from "@/shared/domain/analysis/sceneMaterialSync";
import { parseNativeFourierSpectrumPayload } from "./dispersionModel";
import { dispersionModuleStore } from "./dispersionStore";

let activeSyncedSourceKey: string | null = null;
let inFlightSourceKey: string | null = null;

/**
 * Keeps `dispersionModuleStore` synchronized with the active session's native
 * FEM Fourier dispersion spectrum `I(k, f)` and scene material/field parameters
 * regardless of whether Charts, 2D, or 3D is currently mounted.
 */
export function useDispersionSessionSync(): void {
  const kernel = useContext(KernelContext);
  const activeSourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null);

  useEffect(() => {
    if (!kernel) {
      activeSyncedSourceKey = null;
      inFlightSourceKey = null;
      dispersionModuleStore.setNativeFourierSpectrum(null);
      return;
    }

    const sourceKey = activeSourceId ?? "__current_session__";
    const currentSpectrum = dispersionModuleStore.get().nativeFourierSpectrum;
    if (
      (activeSyncedSourceKey === sourceKey && currentSpectrum !== null) ||
      inFlightSourceKey === sourceKey
    ) {
      return;
    }

    const controller = new AbortController();
    let alive = true;
    inFlightSourceKey = sourceKey;

    const syncSceneMaterial = () => {
      if (activeSyncedSourceKey === sourceKey) return;
      void kernel.api.model
        .scene({ signal: controller.signal })
        .then((scene) => {
          if (!alive || controller.signal.aborted) return;
          activeSyncedSourceKey = sourceKey;
          const patch = extractScenePhysicsMaterialPatch(scene);
          if (patch) {
            dispersionModuleStore.patchMaterial({
              model: "ks_diagonal",
              ...patch,
            });
          }
        })
        .catch(() => {
          // Keep existing analytic parameters when scene endpoint is unavailable.
        });
    };

    syncSceneMaterial();

    void kernel.api.analysis.frequencyDomain
      .eigenFourierSpectrumV1({ signal: controller.signal })
      .then((resource) => {
        if (!alive || controller.signal.aborted) return;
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
  }, [activeSourceId, kernel]);
}
